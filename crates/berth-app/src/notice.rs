//! 系统通知的窗口层判断（S2b 计划 3）。

/// 重连时补丁环形缓冲会重放旧的通知：产生超过 60 秒的不弹。时钟回拨（daemon 的时间晚于
/// 窗口）当作新的。
pub fn fresh(unix_ms: u64, now_ms: u64) -> bool {
    now_ms.saturating_sub(unix_ms) <= 60_000
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_notices_are_dropped() {
        assert!(!fresh(0, 60_001));
        assert!(fresh(1_000, 60_000));
        // 时钟回拨（daemon 的时间比窗口晚）：算新的
        assert!(fresh(70_000, 60_000));
    }
}
