//! daemon 的运行状况（`Request::Stats`、`berth daemon stats`、`doctor`）：每条消息的处理计时、
//! 最慢的一条、检查点耗时、各 pane 的历史占用。

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::daemon::{Daemon, ToDaemon};

/// daemon 的运行计数：处理过多少条消息、排着多少条、上次问以来最慢的一条、上次存检查点花了多久。
pub(crate) struct RunStats {
    pub started: Instant,
    pub handled: u64,
    pub inbound: usize,
    pub slowest: (Duration, String),
    /// 上次存检查点花了多少毫秒（后台线程写）。
    pub checkpoint: Arc<std::sync::atomic::AtomicU64>,
}

impl Default for RunStats {
    fn default() -> Self {
        RunStats {
            started: Instant::now(),
            handled: 0,
            inbound: 0,
            slowest: (Duration::ZERO, String::new()),
            checkpoint: Default::default(),
        }
    }
}

/// 处理一条消息超过多久打一条警告（daemon 线程卡住了：所有 pane 的输入、画面都在等）。
const SLOW_MESSAGE: Duration = Duration::from_millis(50);

impl RunStats {
    pub(crate) fn note(&mut self, kind: MsgLabel, took: Duration) {
        self.handled += 1;
        if took >= SLOW_MESSAGE {
            log::warn!("daemon thread busy {took:?} on {kind}");
        }
        if took > self.slowest.0 {
            self.slowest = (took, kind.to_string());
        }
    }
}

/// 一条消息是什么（计时用；不拷贝内容）。
#[derive(Clone, Copy)]
pub(crate) enum MsgLabel {
    Frame(term_proto::frame::FrameKind),
    Other(&'static str),
}

impl std::fmt::Display for MsgLabel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MsgLabel::Frame(k) => write!(f, "Frame({k:?})"),
            MsgLabel::Other(s) => f.write_str(s),
        }
    }
}

impl ToDaemon {
    pub(crate) fn label(&self) -> MsgLabel {
        MsgLabel::Other(match self {
            ToDaemon::Frame { frame, .. } => return MsgLabel::Frame(frame.kind()),
            ToDaemon::Continue(_) => "Continue",
            ToDaemon::Connect { .. } => "Connect",
            ToDaemon::Disconnect { .. } => "Disconnect",
            ToDaemon::Pane { .. } => "Pane",
            ToDaemon::CloseExpire { .. } => "CloseExpire",
            ToDaemon::NewPane { .. } => "NewPane",
            ToDaemon::HolderStarted { .. } => "HolderStarted",
            ToDaemon::FeedExpire { .. } => "FeedExpire",
            ToDaemon::GitDone { .. } => "GitDone",
            ToDaemon::GitWait { .. } => "GitWait",
            ToDaemon::GitReply { .. } => "GitReply",
            ToDaemon::GitMaintain => "GitMaintain",
            ToDaemon::ReviewDone { .. } => "ReviewDone",
            ToDaemon::SendExpire { .. } => "SendExpire",
            ToDaemon::Reconnected { .. } => "Reconnected",
            ToDaemon::Reconnect { .. } => "Reconnect",
            ToDaemon::Spawned { .. } => "Spawned",
            ToDaemon::Tick { .. } => "Tick",
        })
    }
}

impl Daemon {
    /// 运行状况；最慢的那条读过就清（下次报的是这之后的）。
    pub(crate) fn stats_reply(&mut self) -> term_proto::msg::StatsReply {
        let lagging: std::collections::HashSet<u64> = self
            .panes
            .values()
            .flat_map(|rt| {
                rt.screen
                    .subs
                    .iter()
                    .filter(|(_, s)| s.lagging)
                    .map(|(c, _)| *c)
            })
            .collect();
        let pane_stats = self
            .panes
            .iter()
            .filter_map(|(id, rt)| {
                let st = term_core::TermEngine::scrollback(&rt.term.as_ref()?.term);
                Some(term_proto::msg::PaneStats {
                    pane: id.clone(),
                    history_bytes: st.bytes as u64,
                    history_limit: st.limit as u64,
                    subscribers: rt.screen.subs.len() as u32,
                })
            })
            .collect();
        let (slow, kind) =
            std::mem::replace(&mut self.run_stats.slowest, (Duration::ZERO, String::new()));
        term_proto::msg::StatsReply {
            version: env!("CARGO_PKG_VERSION").into(),
            uptime_s: self.run_stats.started.elapsed().as_secs(),
            panes: self.panes.len() as u32,
            conns: self.conns.len() as u32,
            lagging_conns: lagging.len() as u32,
            handled: self.run_stats.handled,
            inbound_queue: self.run_stats.inbound as u64,
            slowest_ms: slow.as_millis().min(u128::from(u32::MAX)) as u32,
            slowest_kind: kind,
            checkpoint_ms: self
                .run_stats
                .checkpoint
                .load(Ordering::Relaxed)
                .min(u64::from(u32::MAX)) as u32,
            pane_stats,
        }
    }
}
