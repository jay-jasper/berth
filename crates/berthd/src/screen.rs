//! 屏幕同步的编码与决策（S1b 规格 5.2、5.3；docs/08 第 3.4 节的最小子集）。纯逻辑，不碰 IO。

use std::time::{Duration, Instant};

use term_core::{CellWidth, Color, RenderCell, TermEngine, Terminal};
use term_proto::msg::{
    Cluster, CursorShape, DeltaOp, GridSize, RowPatch, RowsOp, Run, ScreenColor, ScreenCursor,
    ScreenDelta, ScreenSnapshot, ScreenStyle, delta_op, screen_color,
};

/// 两次屏幕推送的最小间隔（前沿触发：空闲后的第一次立即发）。
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// DEC 2026 同步输出最多压住推送这么久（docs/08）。
pub const SYNC_TIMEOUT: Duration = Duration::from_millis(150);
/// 每个 pane 的 `PaneActivity` 最多这么久广播一次。
pub const ACTIVITY_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, PartialEq, Eq)]
struct StyleKey {
    fg: Color,
    bg: Color,
    bold: bool,
    inverse: bool,
}

impl StyleKey {
    const DEFAULT: StyleKey = StyleKey {
        fg: Color::Default,
        bg: Color::Default,
        bold: false,
        inverse: false,
    };

    fn of(c: &RenderCell) -> StyleKey {
        StyleKey {
            fg: c.fg(),
            bg: c.bg(),
            bold: c.bold(),
            inverse: c.inverse(),
        }
    }

    /// 默认样式不写（`style` 缺省、`style_id` 为 0 即默认）。
    fn to_proto(self) -> Option<ScreenStyle> {
        if self == StyleKey::DEFAULT {
            return None;
        }
        Some(ScreenStyle {
            fg: color(self.fg),
            bg: color(self.bg),
            bold: self.bold,
            inverse: self.inverse,
        })
    }
}

fn color(c: Color) -> Option<ScreenColor> {
    let v = match c {
        Color::Default => return None,
        Color::Indexed(i) => screen_color::V::Indexed(u32::from(i)),
        Color::Rgb(r, g, b) => {
            screen_color::V::Rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
        }
    };
    Some(ScreenColor { v: Some(v) })
}

fn is_blank(c: &RenderCell) -> bool {
    matches!(c.text(), "" | " ") && StyleKey::of(c) == StyleKey::DEFAULT
}

/// 把一行格编码成整行替换：相邻同样式的格合成一个 run，空白格写成空格，行尾默认样式的
/// 空白不写；宽字符的尾格由头格的 `cells = 2` 隐含。
pub fn encode_row(y: u16, cells: &[RenderCell]) -> RowPatch {
    let end = cells
        .iter()
        .rposition(|c| !is_blank(c))
        .map_or(0, |i| i + 1);
    let mut runs: Vec<Run> = Vec::new();
    let mut current: Option<(StyleKey, Run, bool)> = None; // (样式, run, 需要 clusters)
    for (x, cell) in cells[..end].iter().enumerate() {
        if cell.width() == CellWidth::WideTail {
            continue;
        }
        let text = match cell.text() {
            "" => " ",
            t => t,
        };
        let width = if cell.width() == CellWidth::WideHead {
            2
        } else {
            1
        };
        let style = StyleKey::of(cell);
        if current.as_ref().is_none_or(|(s, _, _)| *s != style) {
            if let Some((_, run, complex)) = current.take() {
                runs.push(finish(run, complex));
            }
            let run = Run {
                x: x as u32,
                style: style.to_proto(),
                ..Default::default()
            };
            current = Some((style, run, false));
        }
        let (_, run, complex) = current.as_mut().expect("run started above");
        run.text.push_str(text);
        run.clusters.push(Cluster {
            bytes: text.len() as u32,
            cells: width,
        });
        *complex |= width != 1 || text.chars().count() != 1;
    }
    if let Some((_, run, complex)) = current {
        runs.push(finish(run, complex));
    }
    RowPatch {
        y: u32::from(y),
        // term-core 还不跟踪折行与行尾占位格（S4）。
        wrapped: false,
        runs,
        trailing_spacer: false,
    }
}

/// 每格都是单个窄字符的 run 用 Narrow 布局（不带 clusters）。
fn finish(mut run: Run, complex: bool) -> Run {
    if !complex {
        run.clusters.clear();
    }
    run
}

/// 光标位置与可见性。term-core 还不跟踪光标形状（DECSCUSR），恒为方块。
pub fn cursor_of(term: &Terminal) -> ScreenCursor {
    let (x, y) = term.cursor();
    ScreenCursor {
        x: u32::from(x),
        y: u32::from(y),
        shape: CursorShape::Block as i32,
        visible: !term.modes().cursor_hidden,
    }
}

/// 一个订阅（客户端 × pane）记住的状态：下一帧的 seq、上次发出去的屏幕。
#[derive(Debug)]
pub struct Subscription {
    /// 下一帧的 seq：单调递增、永不回退。
    pub seq: u64,
    /// 连接队列满过：停发增量，追上后补快照（规格 5.3）。
    pub lagging: bool,
    rows: Vec<RowPatch>,
    cursor: Option<ScreenCursor>,
    size: Option<(u16, u16)>,
    need_snapshot: bool,
}

impl Default for Subscription {
    fn default() -> Self {
        Subscription::new()
    }
}

impl Subscription {
    pub fn new() -> Subscription {
        Subscription {
            seq: 0,
            lagging: false,
            rows: Vec::new(),
            cursor: None,
            size: None,
            need_snapshot: true,
        }
    }

    /// 下一帧发快照（重复订阅、落后后恢复）。
    pub fn force_snapshot(&mut self) {
        self.need_snapshot = true;
    }
}

pub enum Update {
    Snapshot(ScreenSnapshot),
    Delta(ScreenDelta),
}

/// 这个订阅的下一帧：需要快照（新订阅、`force_snapshot`、尺寸变了）时是快照；否则只含变了的
/// 行与光标的增量；什么都没变是 `None`。返回 `Some` 时 seq 加 1 并记下发出的内容。
pub fn next_update(pane: &str, term: &Terminal, sub: &mut Subscription) -> Option<Update> {
    let (cols, rows) = term.size();
    let mut cells = Vec::new();
    let current: Vec<RowPatch> = (0..rows)
        .map(|y| {
            term.snapshot_row(y, &mut cells);
            encode_row(y, &cells)
        })
        .collect();
    let cursor = cursor_of(term);
    let size = Some(GridSize {
        cols: u32::from(cols),
        rows: u32::from(rows),
    });
    let update = if sub.need_snapshot || sub.size != Some((cols, rows)) {
        Update::Snapshot(ScreenSnapshot {
            pane: pane.to_string(),
            seq: sub.seq,
            size,
            rows: current.clone(),
            cursor: Some(cursor.clone()),
        })
    } else {
        let changed: Vec<RowPatch> = current
            .iter()
            .zip(&sub.rows)
            .filter(|(now, before)| now != before)
            .map(|(now, _)| now.clone())
            .collect();
        let mut ops = Vec::new();
        if !changed.is_empty() {
            ops.push(DeltaOp {
                op: Some(delta_op::Op::Rows(RowsOp { rows: changed })),
            });
        }
        if sub.cursor.as_ref() != Some(&cursor) {
            ops.push(DeltaOp {
                op: Some(delta_op::Op::Cursor(cursor.clone())),
            });
        }
        if ops.is_empty() {
            return None;
        }
        Update::Delta(ScreenDelta {
            pane: pane.to_string(),
            seq: sub.seq,
            size,
            ops,
        })
    };
    sub.seq += 1;
    sub.rows = current;
    sub.cursor = Some(cursor);
    sub.size = Some((cols, rows));
    sub.need_snapshot = false;
    Some(update)
}

/// 一块输出之后同步输出的起点：不在同步为 None；这块里看到过一次同步结束（旧的一帧画完、
/// 新的一帧又开始）就从 `now` 重新计时，否则沿用原来的起点。
pub fn sync_since_after(
    prev: Option<Instant>,
    syncing: bool,
    ended: bool,
    now: Instant,
) -> Option<Instant> {
    match (syncing, prev) {
        (false, _) => None,
        (true, Some(since)) if !ended => Some(since),
        (true, _) => Some(now),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlushAt {
    Now,
    At(Instant),
}

/// 什么时候推送：同步输出中且未满 `SYNC_TIMEOUT` 时等到超时；距上次推送不足
/// `FRAME_INTERVAL` 时等到间隔满；否则立即。
pub fn flush_at(now: Instant, last_flush: Option<Instant>, sync_since: Option<Instant>) -> FlushAt {
    if let Some(since) = sync_since
        && now < since + SYNC_TIMEOUT
    {
        return FlushAt::At(since + SYNC_TIMEOUT);
    }
    match last_flush {
        Some(last) if now < last + FRAME_INTERVAL => FlushAt::At(last + FRAME_INTERVAL),
        _ => FlushAt::Now,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendPolicy {
    /// 正常发增量。
    Delta,
    /// 不发：连接队列剩余太少（进入或保持落后）。
    Lag,
    /// 落后后队列消化过半：发一份快照并结束落后。
    Recover,
}

/// 屏幕帧的发送策略：留四分之一的队列给状态补丁，落后后要等剩余容量过半才恢复。
pub fn send_policy(capacity: usize, max: usize, lagging: bool) -> SendPolicy {
    if lagging {
        if capacity >= max / 2 {
            SendPolicy::Recover
        } else {
            SendPolicy::Lag
        }
    } else if capacity > max / 4 {
        SendPolicy::Delta
    } else {
        SendPolicy::Lag
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};
    use term_core::{TermEngine, Terminal};
    use term_proto::msg::{RowPatch, ScreenDelta, delta_op, screen_color};

    fn encode(bytes: &[u8], y: u16) -> RowPatch {
        let mut t = Terminal::new(20, 3);
        t.feed(bytes, &mut Vec::new());
        let mut cells = Vec::new();
        t.snapshot_row(y, &mut cells);
        encode_row(y, &cells)
    }

    fn rows_of(d: &ScreenDelta) -> Vec<RowPatch> {
        d.ops
            .iter()
            .filter_map(|op| match &op.op {
                Some(delta_op::Op::Rows(r)) => Some(r.rows.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    }

    #[test]
    fn encode_row_merges_same_style_and_trims_trailing_blanks() {
        // "ab" 默认样式 + "cd" 红色，之后全是空白
        let row = encode(b"ab\x1b[31mcd\x1b[0m", 0);
        assert_eq!(row.runs.len(), 2);
        assert_eq!((row.runs[0].x, row.runs[0].text.as_str()), (0, "ab"));
        assert_eq!((row.runs[1].x, row.runs[1].text.as_str()), (2, "cd"));
        assert_eq!(
            row.runs[1].style.as_ref().unwrap().fg.as_ref().unwrap().v,
            Some(screen_color::V::Indexed(1))
        );
        assert!(row.runs.iter().all(|r| r.clusters.is_empty()));
    }

    #[test]
    fn encode_row_uses_clusters_for_wide_and_combining() {
        let row = encode("中a e\u{301}".as_bytes(), 0);
        let run = &row.runs[0];
        assert_eq!(run.text, "中a e\u{301}");
        let cl: Vec<(u32, u32)> = run.clusters.iter().map(|c| (c.bytes, c.cells)).collect();
        assert_eq!(cl, vec![(3, 2), (1, 1), (1, 1), (3, 1)]);
    }

    #[test]
    fn first_update_is_snapshot_then_only_changed_rows() {
        let mut t = Terminal::new(20, 3);
        let mut sub = Subscription::new();
        t.feed(b"one\r\ntwo", &mut Vec::new());
        assert!(
            matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 0 && s.rows.len() == 3)
        );
        assert!(next_update("p", &t, &mut sub).is_none());
        t.feed(b"!", &mut Vec::new());
        let Some(Update::Delta(d)) = next_update("p", &t, &mut sub) else {
            panic!("expected a delta")
        };
        assert_eq!(d.seq, 1);
        let ys: Vec<u32> = rows_of(&d).iter().map(|r| r.y).collect();
        assert_eq!(ys, vec![1]);
    }

    #[test]
    fn diff_reports_every_changed_row_after_clear() {
        let mut t = Terminal::new(10, 3);
        let mut sub = Subscription::new();
        t.feed(b"a\r\nb\r\nc", &mut Vec::new());
        next_update("p", &t, &mut sub);
        t.feed(b"\x1b[2J", &mut Vec::new());
        let Some(Update::Delta(d)) = next_update("p", &t, &mut sub) else {
            panic!("expected a delta")
        };
        assert_eq!(rows_of(&d).len(), 3);
    }

    #[test]
    fn resize_and_force_produce_snapshots_with_increasing_seq() {
        let mut t = Terminal::new(10, 3);
        let mut sub = Subscription::new();
        next_update("p", &t, &mut sub); // seq 0
        t.resize(12, 4);
        assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 1));
        sub.force_snapshot();
        assert!(matches!(next_update("p", &t, &mut sub), Some(Update::Snapshot(s)) if s.seq == 2));
    }

    #[test]
    fn flush_is_immediate_after_idle_and_coalesced_in_bursts() {
        let now = Instant::now();
        assert_eq!(flush_at(now, None, None), FlushAt::Now);
        assert_eq!(
            flush_at(now, Some(now - Duration::from_millis(40)), None),
            FlushAt::Now
        );
        let last = now - Duration::from_millis(5);
        assert_eq!(
            flush_at(now, Some(last), None),
            FlushAt::At(last + FRAME_INTERVAL)
        );
        let since = now - Duration::from_millis(10);
        assert_eq!(
            flush_at(now, None, Some(since)),
            FlushAt::At(since + SYNC_TIMEOUT)
        );
        assert_eq!(
            flush_at(now, None, Some(now - Duration::from_millis(200))),
            FlushAt::Now
        );
    }

    #[test]
    fn sync_period_restarts_when_an_end_was_seen() {
        let now = Instant::now();
        let old = now - Duration::from_millis(500);
        // 这块输出里旧的同步结束、新的同步开始：从现在重新计时。
        assert_eq!(sync_since_after(Some(old), true, true, now), Some(now));
        assert_eq!(sync_since_after(Some(old), true, false, now), Some(old));
        assert_eq!(sync_since_after(None, true, false, now), Some(now));
        assert_eq!(sync_since_after(Some(old), false, true, now), None);
    }

    #[test]
    fn send_policy_reserves_a_quarter_and_recovers_at_half() {
        assert_eq!(send_policy(1100, 4096, false), SendPolicy::Delta);
        assert_eq!(send_policy(1024, 4096, false), SendPolicy::Lag);
        assert_eq!(send_policy(2047, 4096, true), SendPolicy::Lag);
        assert_eq!(send_policy(2048, 4096, true), SendPolicy::Recover);
    }
}
