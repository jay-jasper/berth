//! 翻看滚动历史（S5a 规格 6.3）：窗口手上的历史行缓存。历史的唯一来源是 daemon，这里只留看得到的附近几屏。
//!
//! 行用绝对行号（`HistoryRange`）。同一个 `epoch` 里一个行号的内容不变，所以取到了就不用再核对；`epoch` 变了、
//! 宽度变了、来了新的快照（链接表换了）就整个丢掉。

use std::collections::BTreeMap;
use std::ops::Range;

use term_core::RenderCell;
use term_proto::msg::{CommandMark, HistoryFetch, HistoryRange, ImagePlacement};

/// 一次要多少行（daemon 一次最多也是给这么多）。
const FETCH_ROWS: u64 = 512;

/// 一行：格子、是不是折到下一行、是哪条命令的提示符。
pub(crate) type CachedRow = (Vec<RenderCell>, bool, Option<CommandMark>);

#[derive(Debug)]
struct Cached {
    cells: Vec<RenderCell>,
    /// 写满之后折到下一行的。
    wrapped: bool,
    command: Option<CommandMark>,
    /// daemon 给的。否则是从旧画面上抄下来顶着的（刚滚走、还没取到），仍然要取。
    sure: bool,
    /// 连着周围一起要来的：盖着它的图片也一起到了。只要这一行时不带图片。
    whole: bool,
}

#[derive(Debug, Default)]
pub(crate) struct HistoryCache {
    rows: BTreeMap<u64, Cached>,
    /// 图片与它第一行的绝对行号（图片顶上可能已经被淘汰，所以可能比 `first` 小，甚至是负的）。
    images: Vec<(i64, ImagePlacement)>,
    /// 在路上的请求。每个 pane 同时只有一个；daemon 每个请求正好答一条。
    waiting: Option<HistoryFetch>,
    /// 刚得到空的答复，而且问的不是过时的范围：新的范围还在路上，等下一帧屏幕再问。
    refused: bool,
    /// 刚到的答复是 `only` 的。
    partial: bool,
}

impl HistoryCache {
    /// 丢掉内容；在路上的请求照等（它的回复会来）。
    pub fn clear(&mut self) {
        self.rows.clear();
        self.images.clear();
    }

    /// 断线：在路上的请求不会有回复了。
    pub fn disconnected(&mut self) {
        self.waiting = None;
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// daemon 给过这一行。
    pub fn has(&self, at: u64) -> bool {
        self.rows.get(&at).is_some_and(|r| r.sure)
    }

    pub fn row(&self, at: u64) -> Option<(&[RenderCell], bool)> {
        self.rows.get(&at).map(|r| (r.cells.as_slice(), r.wrapped))
    }

    pub fn command(&self, at: u64) -> Option<CommandMark> {
        self.rows.get(&at)?.command
    }

    pub fn images(&self) -> &[(i64, ImagePlacement)] {
        &self.images
    }

    /// 刚从屏幕上滚走的一行：先顶着。
    pub fn guess(
        &mut self,
        at: u64,
        cells: Vec<RenderCell>,
        wrapped: bool,
        command: Option<CommandMark>,
    ) {
        self.rows.entry(at).or_insert(Cached {
            cells,
            wrapped,
            command,
            sure: false,
            whole: false,
        });
    }

    /// `range`：窗口现在知道的范围。答复在路上时范围已经变了的，是问得过时了，可以立刻重新问。
    pub fn answered(&mut self, empty: bool, range: Option<HistoryRange>) {
        let asked = self.waiting.take();
        self.partial = asked.as_ref().is_some_and(|f| !f.only.is_empty());
        let current = asked
            .zip(range)
            .is_some_and(|(f, r)| f.epoch == r.epoch && f.from >= r.first);
        self.refused = empty && current;
    }

    /// 来了一帧屏幕：被拒过的可以再问。
    pub fn retry(&mut self) {
        self.refused = false;
    }

    pub fn insert(
        &mut self,
        from: u64,
        rows: impl IntoIterator<Item = (u64, CachedRow)>,
        images: impl Iterator<Item = ImagePlacement>,
    ) {
        for (at, (cells, wrapped, command)) in rows {
            let row = Cached {
                cells,
                wrapped,
                command,
                sure: true,
                whole: !self.partial || self.rows.get(&at).is_some_and(|r| r.whole),
            };
            self.rows.insert(at, row);
        }
        for mut image in images {
            let at = from as i64 + i64::from(image.row);
            // 一张图会跟着它盖住的每一段行各来一次。
            image.row = 0;
            if !self.images.contains(&(at, image)) {
                self.images.push((at, image));
            }
        }
    }

    /// 只留 `keep` 里的。
    pub fn prune(&mut self, keep: &[Range<u64>]) {
        self.rows
            .retain(|at, _| keep.iter().any(|r| r.contains(at)));
        self.images.retain(|(at, image)| {
            let end = at + (image.y + image.height).ceil() as i64;
            keep.iter()
                .any(|r| *at < r.end as i64 && end > r.start as i64)
        });
    }

    /// 还缺什么：先看得见的，再两边预取的。要发的请求；没有缺的、或者已经有一个在路上时是 None。
    pub fn want(
        &mut self,
        pane: &str,
        range: HistoryRange,
        visible: Range<u64>,
        margin: u64,
    ) -> Option<HistoryFetch> {
        if self.waiting.is_some() || self.refused {
            return None;
        }
        let clamp = |r: Range<u64>| r.start.max(range.first)..r.end.min(range.end);
        let all = clamp(visible.start.saturating_sub(margin)..visible.end.saturating_add(margin));
        let sure = |at: &u64| self.rows.get(at).is_some_and(|r| r.sure && r.whole);
        let from = clamp(visible)
            .find(|at| !sure(at))
            .or_else(|| all.clone().find(|at| !sure(at)))?;
        let end = (from..all.end.min(from + FETCH_ROWS))
            .find(sure)
            .unwrap_or(all.end.min(from + FETCH_ROWS));
        let fetch = HistoryFetch {
            pane: pane.into(),
            epoch: range.epoch,
            from,
            count: (end - from) as u32,
            only: Vec::new(),
        };
        self.waiting = Some(fetch.clone());
        Some(fetch)
    }

    /// 只要这几行里还没有的（只看匹配的行时，挨着的不多）。`rows` 升序。
    pub fn want_only(
        &mut self,
        pane: &str,
        range: HistoryRange,
        rows: &[u64],
    ) -> Option<HistoryFetch> {
        if self.waiting.is_some() || self.refused {
            return None;
        }
        let missing = |at: &u64| {
            (range.first..range.end).contains(at) && !self.rows.get(at).is_some_and(|r| r.sure)
        };
        let only: Vec<u64> = rows.iter().copied().filter(missing).collect();
        let fetch = HistoryFetch {
            pane: pane.into(),
            epoch: range.epoch,
            from: *only.first()?,
            // 旧 daemon 不认识 `only`：只给它第一行，下次再要下一行。
            count: 1,
            only,
        };
        self.waiting = Some(fetch.clone());
        Some(fetch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn range(first: u64, end: u64) -> HistoryRange {
        HistoryRange {
            first,
            end,
            epoch: 3,
        }
    }

    fn ask(c: &mut HistoryCache, r: HistoryRange, visible: Range<u64>) -> Option<Range<u64>> {
        let f = c.want("p", r, visible, 20)?;
        assert_eq!(f.epoch, 3);
        Some(f.from..f.from + u64::from(f.count))
    }

    #[test]
    fn visible_rows_come_first_then_the_margin_and_one_at_a_time() {
        let mut c = HistoryCache::default();
        let r = range(100, 1000);
        assert_eq!(ask(&mut c, r, 500..510), Some(500..530));
        assert_eq!(ask(&mut c, r, 500..510), None, "one in flight");
        c.answered(false, None);
        c.insert(
            500,
            (500..530).map(|at| (at, (Vec::new(), false, None))),
            std::iter::empty(),
        );
        assert_eq!(ask(&mut c, r, 500..510), Some(480..500));
        c.answered(false, None);
        c.insert(
            480,
            (480..500).map(|at| (at, (Vec::new(), false, None))),
            std::iter::empty(),
        );
        assert_eq!(ask(&mut c, r, 500..510), None, "nothing missing");
        // 不出范围；顶着的行仍然去取。
        assert_eq!(ask(&mut c, r, 95..105), Some(100..125));
        c.answered(false, None);
        c.guess(999, Vec::new(), false, None);
        assert_eq!(ask(&mut c, r, 995..1005), Some(995..1000));
        c.answered(false, None);
        let keep = 490..505;
        c.prune(std::slice::from_ref(&keep));
        assert!(c.row(490).is_some() && c.row(489).is_none() && c.row(999).is_none());
    }

    #[test]
    fn a_refused_request_waits_for_the_next_frame() {
        let mut c = HistoryCache::default();
        assert!(ask(&mut c, range(0, 100), 10..20).is_some());
        c.answered(true, Some(range(0, 100)));
        // 别的位置（另一个窗口）也不问：两个窗口轮流被拒会一直转下去。
        assert_eq!(ask(&mut c, range(0, 100), 10..20), None);
        assert_eq!(ask(&mut c, range(0, 100), 50..60), None);
        c.retry();
        // 答复在路上时范围已经变了：问得过时，立刻再问。
        assert_eq!(ask(&mut c, range(0, 100), 10..20), Some(10..40));
        c.answered(true, Some(range(15, 100)));
        assert_eq!(ask(&mut c, range(15, 100), 10..20), Some(15..40));
        c.answered(true, Some(range(15, 100)));
        c.retry();
        assert_eq!(ask(&mut c, range(15, 100), 10..20), Some(15..40));
    }
}
