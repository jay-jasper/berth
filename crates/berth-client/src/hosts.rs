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
    /// 活着的 pane：(id, 标题或程序名)。侧栏菜单里点一个，在本机的分屏里打开它（F5）。
    pub list: Vec<(String, String)>,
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
        list: alive
            .iter()
            .map(|p| {
                let label = if p.title.is_empty() {
                    p.argv
                        .first()
                        .map(|a| a.rsplit(['/', '\\']).next().unwrap_or(a).to_string())
                        .unwrap_or_else(|| p.id.clone())
                } else {
                    p.title.clone()
                };
                (p.id.clone(), label)
            })
            .collect(),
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
        let got = summarize(&s);
        assert_eq!((got.panes, got.working, got.waiting), (3, 1, 2));
    }

    /// 侧栏的菜单列出活着的 pane：标题，没有就用程序名。
    #[test]
    fn live_panes_are_listed_by_title() {
        let s = Snapshot {
            panes: vec![
                PaneState {
                    id: "a".into(),
                    title: "build".into(),
                    argv: vec!["sh".into()],
                    alive: true,
                    ..Default::default()
                },
                PaneState {
                    id: "b".into(),
                    argv: vec!["/usr/bin/claude".into(), "-c".into()],
                    alive: true,
                    ..Default::default()
                },
                PaneState {
                    id: "c".into(),
                    alive: false,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(
            summarize(&s).list,
            vec![("a".into(), "build".into()), ("b".into(), "claude".into())]
        );
    }
}
