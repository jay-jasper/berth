//! 一个窗口看多台机器（ADE F5 第一步）：配置里的每台远端在本机窗口的侧栏里有一行，
//! 后台连着它的 daemon，显示 pane 数、在做的 agent、在等你回答的请求。

use term_proto::msg::{AgentState, Snapshot};

/// 一台机器现在怎样。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub panes: usize,
    /// agent 正在做。
    pub working: usize,
    /// 在等你：挂起的 Feed 请求，加上卡住、出错的 agent。
    pub waiting: usize,
}

pub fn summarize(s: &Snapshot) -> Summary {
    let state = |p: &term_proto::msg::PaneState| {
        p.status
            .as_ref()
            .map(|st| AgentState::try_from(st.state).unwrap_or(AgentState::None))
            .unwrap_or(AgentState::None)
    };
    let alive: Vec<_> = s.panes.iter().filter(|p| p.alive).collect();
    Summary {
        panes: alive.len(),
        working: alive
            .iter()
            .filter(|p| state(p) == AgentState::Working)
            .count(),
        waiting: s.feed.len()
            + alive
                .iter()
                .filter(|p| matches!(state(p), AgentState::Blocked | AgentState::Error))
                .count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use term_proto::msg::{FeedRequest, PaneState, PaneStatus};

    fn pane(alive: bool, state: AgentState) -> PaneState {
        PaneState {
            alive,
            status: (state != AgentState::None).then(|| PaneStatus {
                state: state as i32,
                ..Default::default()
            }),
            ..Default::default()
        }
    }

    #[test]
    fn a_host_is_summed_up() {
        let s = Snapshot {
            panes: vec![
                pane(true, AgentState::Working),
                pane(true, AgentState::Blocked),
                pane(true, AgentState::None),
                pane(false, AgentState::Working),
            ],
            feed: vec![FeedRequest::default()],
            ..Default::default()
        };
        assert_eq!(
            summarize(&s),
            Summary {
                panes: 3,
                working: 1,
                waiting: 2
            }
        );
    }
}
