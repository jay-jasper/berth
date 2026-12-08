//! 屏幕同步的编码与决策（S1b 规格 5.2、5.3；docs/08 第 3.4 节的最小子集）。纯逻辑，不碰 IO。

use std::time::{Duration, Instant};

pub use term_proto::screen::{Subscription, Update, cursor_of, encode_row, next_update};

/// 两次屏幕推送的最小间隔（前沿触发：空闲后的第一次立即发）。
pub const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// DEC 2026 同步输出最多压住推送这么久（docs/08）。
pub const SYNC_TIMEOUT: Duration = Duration::from_millis(150);
/// 每个 pane 的 `PaneActivity` 最多这么久广播一次。
pub const ACTIVITY_INTERVAL: Duration = Duration::from_millis(250);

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
