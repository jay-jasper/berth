//! 按键到上屏的延迟（docs/05 第 7 节的口径：按键事件到达宿主视图 → 对应帧提交）。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

pub struct LatencyStats {
    capacity: usize,
    samples: VecDeque<Duration>,
}

impl LatencyStats {
    pub fn new(capacity: usize) -> LatencyStats {
        LatencyStats {
            capacity: capacity.max(1),
            samples: VecDeque::new(),
        }
    }

    pub fn record(&mut self, sample: Duration) {
        if self.samples.len() == self.capacity {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// 第 p 百分位（0.0–1.0，最近邻法）；没有样本时 None。
    pub fn percentile(&self, p: f64) -> Option<Duration> {
        if self.samples.is_empty() {
            return None;
        }
        let mut sorted: Vec<Duration> = self.samples.iter().copied().collect();
        sorted.sort();
        let n = sorted.len();
        let rank = ((p.clamp(0.0, 1.0) * n as f64).ceil() as usize).clamp(1, n);
        Some(sorted[rank - 1])
    }
}

/// 按键之后多久之内到达的输出算作它的回显。
pub const ECHO_WINDOW: Duration = Duration::from_secs(1);

/// 一次按键从宿主视图收到到对应帧提交：按键之后要有输出到达，下一次上屏才算一个样本。
#[derive(Default)]
pub struct KeyToPresent {
    pending: Option<Instant>,
    output: bool,
}

impl KeyToPresent {
    pub fn new() -> KeyToPresent {
        KeyToPresent::default()
    }

    /// 已有未完成的按键时保留更早的那个。
    pub fn pressed(&mut self, at: Instant) {
        if self.pending.is_none() {
            self.pending = Some(at);
            self.output = false;
        }
    }

    pub fn output_arrived(&mut self) {
        self.output_arrived_at(Instant::now());
    }

    /// 按键之后超过 `ECHO_WINDOW` 才来的输出是命令的结果（`sleep 10` 后回车），不是回显：
    /// 丢弃这次按键，不计样本。
    pub fn output_arrived_at(&mut self, at: Instant) {
        match self.pending {
            Some(t) if at.saturating_duration_since(t) > ECHO_WINDOW => {
                self.pending = None;
                self.output = false;
            }
            Some(_) => self.output = true,
            None => {}
        }
    }

    /// 有按键且有输出才返回样本。
    pub fn presented(&mut self, at: Instant) -> Option<Duration> {
        if !self.output {
            return None;
        }
        self.output = false;
        self.pending.take().map(|t| at.saturating_duration_since(t))
    }
}
