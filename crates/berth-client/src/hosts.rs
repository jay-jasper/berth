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
                // 标题是远端程序设的：截短，别撑坏菜单。
                (p.id.clone(), label.chars().take(60).collect())
            })
            .collect(),
    }
}

/// 在本机 pane 里打开别的机器上的 pane 要跑的命令（F5）。
pub fn attach_argv(berth: &str, host: &str, pane: &str) -> Vec<String> {
    [berth, "attach", "--remote", host, "--force", "--", pane]
        .map(String::from)
        .to_vec()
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

    /// 本机 pane 里跑的命令：pane id 来自远端，放在 `--` 后面（`--force` 之类的 id 不会被当成选项）；
    /// 断线后旧连接可能还占着那个 pane：点「在这里打开」就是要接管。
    #[test]
    fn attach_argv_takes_over_and_keeps_ids_out_of_options() {
        assert_eq!(
            attach_argv("berth", "box", "--force"),
            [
                "berth", "attach", "--remote", "box", "--force", "--", "--force"
            ]
        );
    }

    #[test]
    fn long_titles_are_cut() {
        let s = Snapshot {
            panes: vec![PaneState {
                id: "a".into(),
                title: "x".repeat(500),
                alive: true,
                ..Default::default()
            }],
            ..Default::default()
        };
        assert_eq!(summarize(&s).list[0].1.chars().count(), 60);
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
