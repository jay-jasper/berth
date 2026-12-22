//! 一个窗口里的查找（S5c 计划 3）。daemon 从下往上一批一批给出命中的位置；这里记着它们、数第几处、往前往后走。
//!
//! 已经进了历史的行不会变，那里的命中留着；屏幕上的每来一帧就重找。

use berth_i18n::tr;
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
    /// `text` 是正则；daemon 说它写错了的原因。
    regex: bool,
    error: String,
    /// 能只在哪条命令里找。
    scope: Option<Scope>,
    /// 满过 `MAX_HITS`：更旧的没有列。
    full: bool,
    /// 一处最多跨多少行。
    longest: u64,
    /// 正只在它里面找。
    scoped: bool,
    /// 只看匹配的行。
    pub list: Option<List>,
    /// 行号对不上了：等下一帧带来新的范围再问，不然问一次错一次。
    stalled: bool,
}

/// 能只在它里面找的那条命令。
#[derive(Debug)]
pub(crate) struct Scope {
    pub id: u32,
    pub label: String,
    /// 从哪行到哪行；None = 行号变了（改了宽度、清过历史），正在重新找它在哪里。
    pub rows: Option<std::ops::Range<u64>>,
    /// 问的时候还在跑：结束了要再问一次到哪里为止。
    pub running: bool,
    /// 重新找时，从哪一行往上接着找；None = 从最近的一条找起。
    pub seek: Option<u64>,
}

/// 「只看匹配的行」停在哪里（过滤规格 3.2）。
#[derive(Debug, Default)]
pub(crate) struct List {
    /// 看得见的最底下一条是哪一行；None = 跟着最新的。
    bottom: Option<u64>,
    /// 按着鼠标选的几条：从哪一行到哪一行。
    pub picked: Option<(u64, u64)>,
    /// 按下之后动过：松开时不算点击。
    pub dragged: bool,
    /// 等着这些行到齐了复制。
    pub copying: Vec<u64>,
}

impl Find {
    /// `from`：从哪里往上找第一处。
    pub fn new(pane: &str, text: &str, regex: bool, range: HistoryRange, from: Point) -> Find {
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
            regex,
            error: String::new(),
            scope: None,
            full: false,
            longest: 0,
            scoped: false,
            list: None,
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
        self.error.clear();
        (self.longest, self.full) = (0, false);
        if let Some(list) = &mut self.list {
            *list = List::default();
        }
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
            if let Some(scope) = &mut self.scope {
                (scope.rows, scope.seek) = (None, None);
            }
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
        let (low, high) = self.bounds();
        // 只在一条命令里找：两头超出去的不问。
        self.older = self.older.map(|end| end.min(high)).filter(|end| *end > low);
        if let Some((first, end)) = self.tail {
            let clipped = (first.max(low), end.min(high));
            self.tail = (clipped.0 < clipped.1).then_some(clipped);
            self.searched |= self.tail.is_none();
        }
        let (first, end, tail) = match (self.tail, self.older) {
            (Some((first, end)), older) if older.is_none() || !self.was_tail => {
                self.tail = None;
                (first, end, true)
            }
            (_, Some(end)) => (low, end, false),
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
            match_case: self.match_case(),
            first,
            end,
            regex: self.regex,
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
        self.error = h.error.clone();
        let (low, high) = self.bounds();
        self.hits
            .retain(|hit| hit.0.0 < h.from || hit.0.0 >= asked.end);
        let col = |v: u32| u16::try_from(v).unwrap_or(u16::MAX);
        let had = self.hits.len();
        self.hits.extend(
            h.hits
                .iter()
                .map(|r| ((r.start_row, col(r.start_col)), (r.end_row, col(r.end_col))))
                .filter(|hit| (low..high).contains(&hit.0.0)),
        );
        let rows = |r: &term_proto::msg::OutputRange| r.end_row.saturating_sub(r.start_row);
        self.longest = self.longest.max(h.hits.iter().map(rows).max().unwrap_or(0));
        // 一直有新的命中：丢最旧的，不然越攒越多、每帧越画越慢。
        let over = (had.max(self.hits.len())).saturating_sub(MAX_HITS);
        for _ in 0..over {
            self.hits.pop_first();
        }
        self.full |= self.hits.len() >= MAX_HITS;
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
        if self.full {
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
        let before = self.longest;
        self.hits
            .range(((rows.start.saturating_sub(before), 0), (0, 0))..((rows.end, 0), (0, 0)))
            .filter(move |h| h.1.0 >= rows.start)
    }

    /// 只在一条命令里找时是它的行，否则全部。
    fn bounds(&self) -> (u64, u64) {
        let first = self.range.first;
        match &self.scope {
            // 还不知道它在哪里：先不找，别找到外面去。
            Some(Scope { rows, .. }) if self.scoped => match rows {
                Some(rows) => (rows.start.max(first), rows.end),
                None => (0, 0),
            },
            _ => (first, u64::MAX),
        }
    }

    /// 输入里有大写字母才区分大小写。正则的 `\\W`、`\\S` 这些转义不算。
    fn match_case(&self) -> bool {
        let mut escaped = false;
        self.text.chars().any(|c| {
            let was = escaped;
            escaped = self.regex && !was && c == '\\';
            !was && c.is_uppercase()
        })
    }

    pub fn is_regex(&self) -> bool {
        self.regex
    }

    pub fn set_regex(&mut self, on: bool) {
        self.regex = on;
        let text = std::mem::take(&mut self.text);
        self.set_text(&text);
    }

    /// 能只在哪条命令里找；正在不在。
    pub fn scope(&self) -> Option<(&str, bool)> {
        self.scope.as_ref().map(|s| (s.label.as_str(), self.scoped))
    }

    /// 该问 daemon 那条命令在哪里：刚打开、行号变了、它跑完了。
    pub fn wants_scope(&self) -> Option<Option<u64>> {
        let scope = self.scope.as_ref()?;
        scope.rows.is_none().then_some(scope.seek)
    }

    /// 那条还在跑的命令结束了：再问一次到哪里为止。
    pub fn scope_finished(&mut self, finished: impl FnOnce(u32) -> bool) {
        if let Some(scope) = self.scope.as_mut().filter(|s| s.running && finished(s.id)) {
            (scope.rows, scope.seek, scope.running) = (None, None, false);
        }
    }

    /// daemon 答了一条命令（`id`；提示符在 `row`），`new` 是它的范围（不知道输出是哪一段的没有）。
    /// 返回 false：找不到原来那条了。
    pub fn found_scope(&mut self, id: Option<u32>, new: Option<Scope>, row: u64) -> bool {
        match (&mut self.scope, new) {
            (None, Some(new)) => self.scope = Some(new),
            (None, None) => {}
            (Some(old), Some(new)) if old.rows.is_none() && new.id == old.id => {
                *old = new;
                if self.scoped {
                    self.restart();
                }
            }
            // 比它新的：接着往上找。编号越往上越小。
            (Some(old), _) if old.rows.is_none() && id.is_some_and(|id| id > old.id) => {
                old.seek = Some(row);
            }
            (Some(old), _) if old.rows.is_none() => {
                let was = std::mem::take(&mut self.scoped);
                self.scope = None;
                if was {
                    self.restart();
                }
                return !was;
            }
            _ => {}
        }
        true
    }

    pub fn set_scoped(&mut self, on: bool) {
        if self.scope.is_none() {
            return;
        }
        self.scoped = on;
        let text = std::mem::take(&mut self.text);
        self.set_text(&text);
    }

    // ---- 只看匹配的行

    /// 有命中的各行，从旧到新；一行几处算一条。
    pub fn rows(&self) -> Vec<u64> {
        let mut rows: Vec<u64> = self.hits.iter().map(|h| h.0.0).collect();
        rows.dedup();
        rows
    }

    /// 看得见的那几条，最多 `height` 条。
    pub fn listed(&self, height: usize) -> Vec<u64> {
        let rows = self.rows();
        let bottom = self.list.as_ref().and_then(|l| l.bottom);
        let end = match bottom {
            Some(b) => rows
                .partition_point(|r| *r <= b)
                .max(height.min(rows.len())),
            None => rows.len(),
        };
        rows[end.saturating_sub(height)..end].to_vec()
    }

    /// 往上（正数）、往下翻几条。
    pub fn scroll_list(&mut self, by: i64, height: usize) {
        let rows = self.rows();
        let Some(list) = &mut self.list else { return };
        let end = match list.bottom {
            Some(b) => rows.partition_point(|r| *r <= b),
            None => rows.len(),
        };
        let end = end
            .saturating_add_signed(isize::try_from(by.saturating_neg()).unwrap_or(0))
            .clamp(height.min(rows.len()), rows.len());
        // 翻到底就接着跟最新的。
        list.bottom = match end == rows.len() || end == 0 {
            true => None,
            false => Some(rows[end - 1]),
        };
    }

    /// 往上、往下选一条（不是一处）。
    pub fn step_list(&mut self, up: bool, height: usize) {
        let rows = self.rows();
        let at = self.at.0.0;
        let next = match up {
            true => rows[..rows.partition_point(|r| *r < at)].last(),
            false => rows[rows.partition_point(|r| *r <= at)..].first(),
        };
        if let Some(row) = next {
            self.go_to(*row);
            self.show_current(height);
        }
    }

    /// 选中这一行的第一处。
    pub fn go_to(&mut self, row: u64) {
        let from = ((row, 0), (0, 0));
        if let Some(hit) = self.hits.range(from..).next().filter(|h| h.0.0 == row) {
            (self.at, self.want) = (*hit, None);
        }
    }

    /// 现在这一条滚到看得见的地方。
    pub fn show_current(&mut self, height: usize) {
        let Some(hit) = self.current() else { return };
        let (rows, seen, row) = (self.rows(), self.listed(height), hit.0.0);
        let Some(list) = &mut self.list else { return };
        if seen.last().is_some_and(|last| row > *last) {
            list.bottom = (rows.last() != Some(&row)).then_some(row);
        } else if seen.first().is_some_and(|first| row < *first) {
            let i = rows.partition_point(|r| *r < row);
            list.bottom = rows.get((i + height).saturating_sub(1)).copied();
        }
    }

    pub fn status(&self) -> String {
        if self.text.is_empty() {
            return String::new();
        }
        if !self.searchable() {
            return tr!("要找的文字太长").into();
        }
        if !self.error.is_empty() {
            return tr!("正则写错了：{error}", error = self.error);
        }
        let n = self.hits.len();
        if self.scoped && self.wants_scope().is_some() {
            return tr!("正在找那条命令").into();
        }
        let more = if self.full {
            tr!("以上（只列了最近的）")
        } else if !self.done() {
            tr!("，还在找")
        } else {
            ""
        };
        match self.current() {
            _ if n == 0 && more.is_empty() => tr!("没有找到").into(),
            _ if n == 0 => tr!("正在找").into(),
            // 从最新的数起：往上找着的时候编号不变。
            Some(hit) => {
                let nth = self.hits.range(hit..).count();
                tr!(
                    "第 {nth} 处，共 {n} 处{more}",
                    nth = nth,
                    n = n,
                    more = more
                )
            }
            None => tr!("共 {n} 处{more}", n = n, more = more),
        }
    }
}
